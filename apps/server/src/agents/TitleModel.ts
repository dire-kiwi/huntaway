import { Context, Deferred, Effect, Exit, Layer, Option, Redacted, Ref, Result, Schema } from "effect"
import type { Agent, Task } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import type { TaskRepo } from "../tasks/TaskRepo.ts"
import { AcpQueries } from "./AcpQueries.ts"
import { CodexQueries } from "./CodexQueries.ts"
import { claudeCallEnv } from "./configEnv.ts"
import { spentFromClaude } from "./tokens/calls.ts"
import type { Spent } from "./tokens/calls.ts"
import { field } from "./tokens/counts.ts"

export interface TitleAnswer {
  readonly reply: Result.Result<string, string>
  readonly spent: Spent | null
}

export const TITLE_TIMEOUT = "60 seconds"
const ResultJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))

/** The config a task runs on: its own, else (with no conversation yet) its project's or profile's first. */
export const taskAgentConfig = Effect.fnUntraced(function* (configs: AgentConfigRepo["Service"], tasks: TaskRepo["Service"], task: Task) {
  if (task.claude_config_id !== null) {
    const own = yield* configs.get(task.claude_config_id)
    if (Option.isSome(own)) return own.value
  } else if (task.session_id !== null) return null
  const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
  const [first] = yield* tasks.configs(task.profile_id, project)
  return first === undefined ? null : Option.getOrNull(yield* configs.get(first))
})

interface Queued {
  readonly reply: string
  readonly gate: Deferred.Deferred<void> | null
  readonly took: Deferred.Deferred<void> | null
}

interface ScriptState {
  readonly reply: string | null
  readonly queued: ReadonlyArray<Queued>
  readonly asked: ReadonlyArray<string>
  readonly runtimes: ReadonlyArray<Agent>
  readonly spent: Spent | null
}

type Ask = (config: AgentConfigRow | null, system: string, input: string) => Effect.Effect<TitleAnswer>

export class TitleScript extends Context.Service<
  TitleScript,
  {
    readonly ask: Ask
    readonly setReply: (reply: string | null) => Effect.Effect<void>
    readonly push: (reply: string, options?: { readonly gate?: Deferred.Deferred<void>; readonly took?: Deferred.Deferred<void> }) => Effect.Effect<void>
    readonly setSpent: (spent: Spent | null) => Effect.Effect<void>
    readonly asked: Effect.Effect<ReadonlyArray<string>>
    readonly runtimes: Effect.Effect<ReadonlyArray<Agent>>
  }
>()("huntaway-server/agents/TitleModel/TitleScript") {}

const makeScript = Effect.gen(function* () {
  const state = yield* Ref.make<ScriptState>({ reply: null, queued: [], asked: [], runtimes: [], spent: null })
  const ask: Ask = (cfg, _system, input) =>
    Effect.gen(function* () {
      const s = yield* Ref.modify(state, (now): readonly [ScriptState, ScriptState] => [
        now,
        { ...now, queued: now.queued.slice(1), asked: [...now.asked, input], runtimes: [...now.runtimes, cfg?.agent ?? "claude"] },
      ])
      const queued = s.queued[0]
      if (queued !== undefined) {
        if (queued.took !== null) yield* Deferred.done(queued.took, Exit.void)
        if (queued.gate !== null) yield* Deferred.await(queued.gate)
        return { reply: Result.succeed(queued.reply), spent: s.spent } satisfies TitleAnswer
      }
      return { reply: s.reply === null ? Result.fail("no title in tests") : Result.succeed(s.reply), spent: s.spent } satisfies TitleAnswer
    })
  return TitleScript.of({
    ask,
    setReply: (reply) => Ref.update(state, (s) => ({ ...s, reply })),
    push: (reply, options = {}) =>
      Ref.update(state, (s) => ({ ...s, queued: [...s.queued, { reply, gate: options.gate ?? null, took: options.took ?? null }] })),
    setSpent: (spent) => Ref.update(state, (s) => ({ ...s, spent })),
    asked: Effect.map(Ref.get(state), (s) => s.asked),
    runtimes: Effect.map(Ref.get(state), (s) => s.runtimes),
  })
})

export class TitleModel extends Context.Service<TitleModel, { readonly ask: Ask }>()("huntaway-server/agents/TitleModel") {
  static readonly layer = Layer.effect(
    TitleModel,
    Effect.gen(function* () {
      const proc = yield* Proc
      const config = yield* ServerConfig
      const dataDir = yield* DataDir
      const configs = yield* AgentConfigRepo
      const codex = yield* CodexQueries
      const acp = yield* AcpQueries

      const ask = Effect.fn("TitleModel.ask")(function* (given: AgentConfigRow | null, system: string, input: string) {
        if (given !== null && given.agent === "codex") return yield* codex.title(given, dataDir.root, system, input)
        if (given !== null && given.agent === "acp") return yield* acp.title(given, system, input)
        const args = [
          "-p",
          "--model",
          "haiku",
          "--output-format",
          "json",
          "--tools",
          "",
          "--strict-mcp-config",
          "--no-session-persistence",
          "--disable-slash-commands",
          "--system-prompt",
          system,
        ]
        const apiKey = given === null ? null : (yield* configs.keys(given.id)).api_key
        const env = { ...config.agentEnv, ...(given === null ? {} : claudeCallEnv(given, apiKey === null ? null : Redacted.value(apiKey), config.home)) }
        const run = yield* proc.run(config.claudeBin, args, { cwd: dataDir.root, env, stdin: input, timeout: TITLE_TIMEOUT }).pipe(Effect.result)
        if (Result.isFailure(run)) return { reply: Result.fail(run.failure.reason), spent: null } satisfies TitleAnswer
        const out = run.success
        const parsed = ResultJson(out.stdout)
        const result = Option.isSome(parsed) && field(parsed.value, "type") === "result" ? parsed.value : null
        const spent = result === null ? null : spentFromClaude(result)
        const failed = (reason: string): TitleAnswer => ({ reply: Result.fail(reason), spent })
        if (out.code !== 0) return failed(`claude exited with exit status: ${out.code}: ${out.stderr.trim()}`)
        if (result === null) return failed("claude's reply isn't a result")
        const text = field(result, "result")
        if (field(result, "is_error") === true) return failed(`claude failed: ${typeof text === "string" ? text : ""}`)
        return { reply: Result.succeed(typeof text === "string" ? text : ""), spent } satisfies TitleAnswer
      })

      return TitleModel.of({ ask })
    }),
  )

  static readonly layerScripted = Layer.effect(
    TitleModel,
    Effect.map(Effect.service(TitleScript), (script) => TitleModel.of({ ask: script.ask })),
  ).pipe(Layer.provideMerge(Layer.effect(TitleScript, makeScript)))
}
