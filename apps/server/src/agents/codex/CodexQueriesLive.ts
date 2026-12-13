import { Clock, Effect, Layer, Ref, Result } from "effect"
import type { Scope } from "effect"
import { ChildProcessSpawner } from "effect/process"
import { ServerConfig, VERSION } from "../../platform/ServerConfig.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import { CodexQueries, CodexUnavailable, configModelsWith } from "../CodexQueries.ts"
import { configDir } from "../configEnv.ts"
import type { TitleAnswer } from "../TitleModel.ts"
import type { Spent } from "../tokens/calls.ts"
import { spentFromCodex } from "../tokens/calls.ts"
import { field, strField } from "./items.ts"
import { parseModels, parseSkills, planType, rateLimits, titleModel } from "./queries.ts"
import type { CodexModel, CodexSkill } from "./queries.ts"
import { appServer, errorText } from "./rpc.ts"
import type { AppServer, AppServerError } from "./rpc.ts"

const MODELS_FOR_MS = 600_000
const SKILLS_FOR_MS = 60_000
const QUERY_TIMEOUT = "20 seconds"
const TITLE_TIMEOUT = "60 seconds"

interface Cached<A> {
  readonly at: number
  readonly value: A
}

export const CodexQueriesLive = Layer.effect(
  CodexQueries,
  Effect.gen(function* () {
    const config = yield* ServerConfig
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const repo = yield* AgentConfigRepo
    const models = yield* Ref.make<ReadonlyMap<string, Cached<ReadonlyArray<CodexModel>>>>(new Map())
    const skills = yield* Ref.make<ReadonlyMap<string, Cached<ReadonlyArray<CodexSkill>>>>(new Map())

    const homeOf = (cfg: AgentConfigRow) => configDir(cfg, config.home)

    const start = (cfg: AgentConfigRow, cwd: string): Effect.Effect<AppServer, AppServerError, Scope.Scope> =>
      Effect.gen(function* () {
        const server = yield* appServer({
          program: config.codexBin,
          cwd,
          env: { ...config.agentEnv, CODEX_HOME: homeOf(cfg) },
          stderr: "ignore",
        })
        yield* server.initialize(config.version || VERSION)
        return server
      }).pipe(Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner))

    const query = <A>(cfg: AgentConfigRow, work: (server: AppServer) => Effect.Effect<A, AppServerError>) =>
      Effect.scoped(Effect.flatMap(start(cfg, config.tmpDir), work)).pipe(
        Effect.timeoutOrElse({
          duration: QUERY_TIMEOUT,
          orElse: () => Effect.fail(new CodexUnavailable({ reason: "codex app-server didn't answer" })),
        }),
        Effect.mapError((e) => (e._tag === "CodexUnavailable" ? e : new CodexUnavailable({ reason: errorText(e) }))),
      )

    const fresh = <A>(cache: Ref.Ref<ReadonlyMap<string, Cached<A>>>, key: string, forMs: number) =>
      Effect.gen(function* () {
        const hit = (yield* Ref.get(cache)).get(key)
        return hit !== undefined && (yield* Clock.currentTimeMillis) - hit.at < forMs ? hit.value : null
      })
    const keep = <A>(cache: Ref.Ref<ReadonlyMap<string, Cached<A>>>, key: string, value: A) =>
      Effect.flatMap(Clock.currentTimeMillis, (at) => Ref.update(cache, (all) => new Map([...all, [key, { at, value }]])))

    const saveModels = Effect.fnUntraced(function* (cfg: AgentConfigRow, reply: unknown) {
      const list = parseModels(reply)
      yield* keep(models, homeOf(cfg), list)
      return list
    })

    const listModels = Effect.fn("CodexQueries.models")(function* (cfg: AgentConfigRow) {
      return (yield* fresh(models, homeOf(cfg), MODELS_FOR_MS)) ?? (yield* saveModels(cfg, yield* query(cfg, (s) => s.request("model/list", {}))))
    })

    const listSkills = Effect.fn("CodexQueries.skills")(function* (cfg: AgentConfigRow, cwd: string | null) {
      const key = `${homeOf(cfg)}\0${cwd ?? ""}`
      const hit = yield* fresh(skills, key, SKILLS_FOR_MS)
      if (hit !== null) return hit
      const list = parseSkills(yield* query(cfg, (s) => s.request("skills/list", { cwds: cwd === null ? [] : [cwd] })))
      yield* keep(skills, key, list)
      return list
    })

    const readLimits = Effect.fn("CodexQueries.rateLimits")(function* (cfg: AgentConfigRow) {
      const rl = field(yield* query(cfg, (s) => s.request("account/rateLimits/read", null)), "rateLimits")
      return { plan: planType(rl), limits: rateLimits(rl) }
    })

    const writeTitle = (cfg: AgentConfigRow, cwd: string, instructions: string, input: string, spent: Ref.Ref<Spent | null>) =>
      Effect.gen(function* () {
        const server = yield* start(cfg, cwd)
        const read = yield* server.request("config/read", { includeLayers: false, cwd })
        const list =
          (yield* fresh(models, homeOf(cfg), MODELS_FOR_MS)) ??
          (yield* server.request("model/list", {}).pipe(
            Effect.flatMap((reply) => saveModels(cfg, reply)),
            Effect.catch((e) => Effect.logWarning(`codex: listing models for a title: ${errorText(e)}`).pipe(Effect.as([]))),
          ))
        const pick = titleModel(list)
        const have = field(field(read, "config"), "mcp_servers")
        const servers = Object.fromEntries(Object.keys(have !== null && typeof have === "object" ? have : {}).map((name) => [name, { enabled: false }]))
        const started = yield* server.request("thread/start", {
          cwd,
          ephemeral: true,
          approvalPolicy: "never",
          sandbox: "read-only",
          baseInstructions: instructions,
          developerInstructions: "",
          ...(pick.model === null ? {} : { model: pick.model }),
          config: {
            mcp_servers: servers,
            project_doc_max_bytes: 0,
            web_search: "disabled",
            "features.shell_tool": false,
            "features.apply_patch_freeform": false,
            "features.multi_agent": false,
            "features.apps": false,
          },
        })
        const thread = strField(field(started, "thread"), "id")
        if (thread === null) return Result.fail("no title thread id")
        const model = strField(started, "model") || "codex"
        yield* server.request("turn/start", { threadId: thread, effort: pick.effort, input: [{ type: "text", text: input, text_elements: [] }] })
        let title = ""
        while (true) {
          const msg = yield* server.next
          if (msg === null) return Result.fail("codex app-server exited before writing a title")
          if ("id" in msg) {
            yield* server.respondError(msg["id"], "Tools are unavailable while writing a task title")
            continue
          }
          const p = msg["params"]
          if (strField(p, "threadId") !== thread) continue
          const method = msg["method"]
          if (method === "thread/tokenUsage/updated") yield* Ref.set(spent, spentFromCodex(model, field(p, "tokenUsage")))
          else if (method === "item/completed" && strField(field(p, "item"), "type") === "agentMessage") title = strField(field(p, "item"), "text") ?? ""
          else if (method === "turn/completed")
            return strField(field(p, "turn"), "status") === "completed" ? Result.succeed(title) : Result.fail("codex title turn failed")
        }
      }).pipe(Effect.scoped)

    const title = Effect.fn("CodexQueries.title")(function* (cfg: AgentConfigRow, cwd: string, instructions: string, input: string) {
      const spent = yield* Ref.make<Spent | null>(null)
      const reply = yield* writeTitle(cfg, cwd, instructions, input, spent).pipe(
        Effect.timeoutOrElse({ duration: TITLE_TIMEOUT, orElse: () => Effect.succeed(Result.fail("codex title timed out: deadline has elapsed")) }),
        Effect.catch((e) => Effect.succeed(Result.fail(errorText(e)))),
      )
      const answer: TitleAnswer = { reply, spent: yield* Ref.get(spent) }
      return answer
    })

    return CodexQueries.of({ models: listModels, configModels: configModelsWith(repo, listModels), skills: listSkills, rateLimits: readLimits, title })
  }),
)
