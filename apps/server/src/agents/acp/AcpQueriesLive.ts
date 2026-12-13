import { Clock, Effect, FileSystem, Layer, Ref, Result, Schema } from "effect"
import type { AgentModel } from "@huntaway/contracts"
import { commandLine, isAntigravity } from "@huntaway/shared"
import { Proc } from "../../platform/Proc.ts"
import { ServerConfig } from "../../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { AcpQueries, AcpUnavailable, acpConfigModelsWith, modelsFromListing, signInReason, titleFromTurn } from "../AcpQueries.ts"
import { acpHomeEnv, configDir } from "../configEnv.ts"
import type { TitleAnswer } from "../TitleModel.ts"
import { AcpSpec } from "./spec.ts"
import { antigravityLimits } from "./usage.ts"

// `AcpQueries` against the agent itself (HE-69): `<launcher> acp-run --list-models <spec.json>`, a spec with a fresh temp
// folder as its working directory, the config's command line and home, and nothing else, given up after 30 seconds. It
// prints one JSON line (`ModelListing`) and exits 0, or exits 3 when the agent needs a sign-in. The models are kept 10
// minutes per config, in memory.
//
// HE-150: an Antigravity config's plan limits are `agy usage --json`'s, its official command: Google flags accounts whose
// quota is read from its internal API. The account has to be the one the config's runs use. `agy` (seen with 1.5.25)
// keeps one sign-in in the OS's keyring, whatever its home, and only without a keyring (or over SSH) a file in its home;
// `agy acp` takes that home from `GEMINI_HOME`, but `agy usage` only from `HOME`. So a config with a folder of its own is
// asked about with a `HOME` made for the question, holding a copy of the folder's sign-in if it has one: `agy` then
// chooses between the keyring and the file as it does for a run. On a Mac the keychain is found through `HOME`, so a
// folder without a sign-in file is asked about with the user's own.

/** How long the models are kept. */
const MODELS_FOR_MS = 600_000
const QUERY_TIMEOUT = "30 seconds"
const TITLE_TIMEOUT = "60 seconds"
/** `acp-run --list-models`' exit code for an agent that isn't signed in. */
const SIGNED_OUT = 3

interface Cached {
  readonly at: number
  readonly value: ReadonlyArray<AgentModel>
}

const encodeSpec = Schema.encodeEffect(Schema.fromJsonString(AcpSpec))

/** The sign-in `agy` keeps in its home without a keyring: the ACP server's, and the CLI's (the one `agy usage` reads). */
const TOKEN = "antigravity-oauth-token"
const TOKENS = [`antigravity-acp/${TOKEN}`, `antigravity-cli/${TOKEN}`] as const

/** The last line of what it said, for a failure's reason. */
const lastLine = (text: string): string => text.trim().split("\n").at(-1)?.trim().slice(0, 300) ?? ""

export const AcpQueriesLive = Layer.effect(
  AcpQueries,
  Effect.gen(function* () {
    const config = yield* ServerConfig
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const repo = yield* AgentConfigRepo
    const cache = yield* Ref.make<ReadonlyMap<string, Cached>>(new Map())

    /** Asks the agent, in a temp folder that goes once it has answered. */
    const ask = (cfg: AgentConfigRow, exe: string) =>
      Effect.scoped(
        Effect.gen(function* () {
          const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-acp-" })
          const { program, args } = commandLine(cfg.command)
          const spec: AcpSpec = {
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
          }
          const file = `${dir}/spec.json`
          yield* fs.writeFileString(file, yield* encodeSpec(spec))
          return yield* proc.run(exe, ["acp-run", "--list-models", file], {
            cwd: dir,
            timeout: QUERY_TIMEOUT,
            env: { ...config.agentEnv, ...acpHomeEnv(cfg, config.home) },
          })
        }),
      ).pipe(Effect.mapError((e) => new AcpUnavailable({ reason: e._tag === "ProcFailed" ? e.reason : e.message })))

    const models = Effect.fn("AcpQueries.models")(function* (cfg: AgentConfigRow) {
      const key = `${cfg.id}\0${cfg.command ?? ""}\0${cfg.config_dir}`
      const now = yield* Clock.currentTimeMillis
      const hit = (yield* Ref.get(cache)).get(key)
      if (hit !== undefined && now - hit.at < MODELS_FOR_MS) return hit.value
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

    /** The home to ask about `cfg`'s account with: the user's (null), or one in `dir` with the sign-in of its folder. */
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
          // Only the user can read it, and it goes once `agy` has answered.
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
      const read = antigravityLimits(out.stdout)
      return read ?? (yield* new AcpUnavailable({ reason: "Antigravity's limits didn't read" }))
    })

    const title = Effect.fn("AcpQueries.title")(function* (cfg: AgentConfigRow, instructions: string, input: string) {
      if (config.exe === null)
        return {
          reply: Result.fail("this server wasn't started by its launcher (bin/huntaway), so it can't ask an ACP agent"),
          spent: null,
        } satisfies TitleAnswer
      const exe = config.exe
      const run = yield* Effect.scoped(
        Effect.gen(function* () {
          const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-acp-" })
          const { program, args } = commandLine(cfg.command)
          const spec: AcpSpec = {
            cwd: dir,
            program,
            args,
            session_id: null,
            model: null,
            effort: null,
            cheap_model: true,
            mode: "default",
            system_prompt: instructions,
            input: false,
            requests_on_output: false,
            mcp_servers: [],
          }
          const file = `${dir}/spec.json`
          yield* fs.writeFileString(file, yield* encodeSpec(spec))
          return yield* proc.run(exe, ["acp-run", file], {
            cwd: dir,
            timeout: TITLE_TIMEOUT,
            env: { ...config.agentEnv, ...acpHomeEnv(cfg, config.home) },
            stdin: input,
          })
        }),
      ).pipe(Effect.result)
      if (Result.isFailure(run)) {
        const e = run.failure
        return { reply: Result.fail(e._tag === "ProcFailed" ? e.reason : e.message), spent: null } satisfies TitleAnswer
      }
      const out = run.success
      const turn = titleFromTurn(out.stdout)
      if (out.code === SIGNED_OUT) return { reply: Result.fail(signInReason(cfg.command)), spent: turn.spent } satisfies TitleAnswer
      if (out.code !== 0)
        return { reply: Result.fail(turn.error ?? (lastLine(out.stderr) || `acp-run exited with ${out.code}`)), spent: turn.spent } satisfies TitleAnswer
      if (turn.error !== null) return { reply: Result.fail(turn.error), spent: turn.spent } satisfies TitleAnswer
      if (!turn.completed) return { reply: Result.fail("acp-run exited before writing a title"), spent: turn.spent } satisfies TitleAnswer
      return { reply: Result.succeed(turn.title), spent: turn.spent } satisfies TitleAnswer
    })

    return AcpQueries.of({ models, configModels: acpConfigModelsWith(repo, models), limits, title })
  }),
)
