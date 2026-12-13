import { Clock, Effect, FileSystem, Layer, Ref, Schema } from "effect"
import type { AgentModel } from "@huntaway/contracts"
import { commandLine, isAntigravity } from "@huntaway/shared"
import { Proc } from "../../platform/Proc.ts"
import { ServerConfig } from "../../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { AcpQueries, AcpUnavailable, acpConfigModelsWith, modelsFromListing, signInReason } from "../AcpQueries.ts"
import { acpHomeEnv, configDir } from "../configEnv.ts"
import { AcpSpec } from "./spec.ts"
import { antigravityLimits } from "./usage.ts"

const MODELS_FOR_MS = 600_000
const QUERY_TIMEOUT = "30 seconds"
const SIGNED_OUT = 3
const encodeSpec = Schema.encodeEffect(Schema.fromJsonString(AcpSpec))
const TOKEN = "antigravity-oauth-token"
const TOKENS = [`antigravity-acp/${TOKEN}`, `antigravity-cli/${TOKEN}`] as const
const lastLine = (text: string): string => text.trim().split("\n").at(-1)?.trim().slice(0, 300) ?? ""

export const AcpQueriesLive = Layer.effect(
  AcpQueries,
  Effect.gen(function* () {
    const config = yield* ServerConfig
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const repo = yield* AgentConfigRepo
    const cache = yield* Ref.make<ReadonlyMap<string, { readonly at: number; readonly value: ReadonlyArray<AgentModel> }>>(new Map())

    const ask = (cfg: AgentConfigRow, exe: string) =>
      Effect.scoped(
        Effect.gen(function* () {
          const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-acp-" })
          const { program, args } = commandLine(cfg.command)
          const file = `${dir}/spec.json`
          yield* fs.writeFileString(
            file,
            yield* encodeSpec({
              cwd: dir,
              program,
              args,
              session_id: null,
              model: null,
              effort: null,
              mode: "default",
              system_prompt: "",
              input: false,
              requests_on_output: false,
              mcp_servers: [],
            }),
          )
          return yield* proc.run(exe, ["acp-run", "--list-models", file], {
            cwd: dir,
            timeout: QUERY_TIMEOUT,
            env: { ...config.agentEnv, ...acpHomeEnv(cfg, config.home) },
          })
        }),
      ).pipe(Effect.mapError((e) => new AcpUnavailable({ reason: e._tag === "ProcFailed" ? e.reason : e.message })))

    const models = Effect.fn("AcpQueries.models")(function* (cfg: AgentConfigRow) {
      const key = `${cfg.id}\0${cfg.command ?? ""}\0${cfg.config_dir}`
      const hit = (yield* Ref.get(cache)).get(key)
      if (hit !== undefined && (yield* Clock.currentTimeMillis) - hit.at < MODELS_FOR_MS) return hit.value
      if (config.exe === null)
        return yield* new AcpUnavailable({ reason: "this server wasn't started by its launcher (bin/huntaway), so it can't ask an ACP agent" })
      const out = yield* ask(cfg, config.exe)
      if (out.code === SIGNED_OUT) return yield* new AcpUnavailable({ reason: signInReason(cfg.command) })
      if (out.code !== 0) return yield* new AcpUnavailable({ reason: lastLine(out.stderr) || `acp-run --list-models exited with ${out.code}` })
      const list = modelsFromListing(out.stdout)
      if (list === null) return yield* new AcpUnavailable({ reason: "the agent's models didn't read" })
      const at = yield* Clock.currentTimeMillis
      yield* Ref.update(cache, (all) => new Map([...all, [key, { at, value: list }]]))
      return list
    })

    // agy usage reads HOME rather than GEMINI_HOME; isolate custom config_dir token into a temp HOME.
    const usageHome = Effect.fnUntraced(function* (cfg: AgentConfigRow, dir: string) {
      const folder = configDir(cfg, config.home).replace(/\/+$/, "")
      if (folder === `${config.home}/.gemini`) return null
      for (const token of TOKENS) {
        if (!(yield* fs.exists(`${folder}/${token}`))) continue
        yield* fs.makeDirectory(`${dir}/.gemini/antigravity-cli`, { recursive: true })
        yield* fs.copyFile(`${folder}/${token}`, `${dir}/.gemini/${TOKENS[1]}`)
        return dir
      }
      return config.platform.startsWith("mac-") ? null : dir
    })

    const limits = Effect.fn("AcpQueries.limits")(function* (cfg: AgentConfigRow) {
      if (!isAntigravity(cfg)) return yield* new AcpUnavailable({ reason: "Only Antigravity's limits can be read" })
      const { program } = commandLine(cfg.command)
      const out = yield* Effect.scoped(
        Effect.gen(function* () {
          const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-agy-" })
          const home = yield* usageHome(cfg, dir)
          return yield* proc.run(program, ["usage", "--json"], {
            cwd: dir,
            timeout: QUERY_TIMEOUT,
            env: { ...config.agentEnv, ...(home === null ? {} : { HOME: home }), AGY_CLI_DISABLE_AUTO_UPDATE: "true" },
            stdin: "",
          })
        }),
      ).pipe(Effect.mapError((e) => new AcpUnavailable({ reason: e._tag === "ProcFailed" ? e.reason : e.message })))
      if (out.code !== 0) {
        const reason = /please sign in/i.test(out.stderr)
          ? signInReason(cfg.command)
          : out.stderr.includes('unexpected argument "usage"')
            ? "Update Antigravity to 1.5.22 or later to see its limits"
            : lastLine(out.stderr) || `agy usage exited with ${out.code}`
        return yield* new AcpUnavailable({ reason })
      }
      return antigravityLimits(out.stdout) ?? (yield* new AcpUnavailable({ reason: "Antigravity's limits didn't read" }))
    })

    return AcpQueries.of({ models, configModels: acpConfigModelsWith(repo, models), limits })
  }),
)
