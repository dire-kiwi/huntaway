import { Context, Effect, FileSystem, Layer, Option, Path, Ref, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { AgentConfigId, Conflict, Invalid } from "@huntaway/contracts"
import type { AgentConfig, AgentConfigPatch, NewAgentConfig } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { expandTilde } from "../settings/Folders.ts"
import { AgentConfigRepo } from "./AgentConfigRepo.ts"
import type { AgentConfigColumns, AgentConfigRow } from "./AgentConfigRepo.ts"
import { startsChanged } from "./assistantStart.ts"
import { refuseWhileRunning } from "./checks.ts"
import { ProfileRepo } from "./ProfileRepo.ts"
import { ThreadRepick } from "./ThreadRepick.ts"

export class AgentConfigNotFound extends Schema.TaggedError<AgentConfigNotFound, { readonly brand: unique symbol }>()("AgentConfigNotFound", {
  id: Schema.String,
}) {}

const PROXY_FIELDS = ["api_url", "api_key", "management_key"] as const

export const checkProxyFields = (given: Pick<NewAgentConfig, (typeof PROXY_FIELDS)[number]>): Effect.Effect<AgentConfigColumns, Invalid> =>
  Effect.gen(function* () {
    const out: { api_url?: string | null; api_key?: string | null; management_key?: string | null } = {}
    for (const key of PROXY_FIELDS) {
      const v = given[key]
      if (v === undefined) continue
      let text = v?.trim() ?? ""
      if (key === "api_url" && text !== "") {
        if (!/^[A-Za-z][A-Za-z0-9+.-]*:/.test(text) || !URL.canParse(text)) return yield* new Invalid({ field: key, reason: "api_url isn't a URL" })
        const url = new URL(text)
        if (!["http:", "https:"].includes(url.protocol) || url.hostname === "")
          return yield* new Invalid({ field: key, reason: "api_url must be an http:// or https:// URL" })
        text = text.replace(/\/+$/, "")
      }
      out[key] = text === "" ? null : text
    }
    return out
  })

const SettingsJson = Schema.fromJsonString(Schema.Struct({ env: Schema.optional(Schema.Struct({ ANTHROPIC_BASE_URL: Schema.optional(Schema.String) })) }))
export const settingsBaseUrl = (text: string): Effect.Effect<string | null> =>
  Schema.decodeEffect(SettingsJson)(text).pipe(
    Effect.map((v) => {
      const url = v.env?.ANTHROPIC_BASE_URL?.trim() ?? ""
      return /^https?:\/\/[^/]/i.test(url) ? url.replace(/\/+$/, "") : null
    }),
    Effect.orElseSucceed(() => null),
  )

const toWire = (row: AgentConfigRow, known: ReadonlyMap<string, string | null>): AgentConfig => ({
  ...row,
  command: row.agent === "acp" ? row.command : null,
  api_url: row.agent !== "claude" ? null : row.api_url,
  settings_api_url: row.agent !== "claude" ? null : (known.get(row.config_dir) ?? null),
})

const commandColumn = (command: string | null | undefined): { readonly command?: string | null } =>
  command === undefined ? {} : { command: command?.trim() || null }

export class AgentConfigs extends Context.Service<AgentConfigs>()("huntaway-server/profiles/AgentConfigs", {
  make: Effect.gen(function* () {
    const repo = yield* AgentConfigRepo
    const profiles = yield* ProfileRepo
    const threadRepick = yield* ThreadRepick
    const db = yield* Db
    const events = yield* Events
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const config = yield* ServerConfig
    const random = yield* SecureRandom.SecureRandom
    const urls = yield* Ref.make<ReadonlyMap<string, string | null>>(new Map())

    const readUrl = (dir: string) =>
      fs.readFileString(path.join(expandTilde(dir.trim() === "" ? "~/.claude" : dir, config.home), "settings.json")).pipe(
        Effect.flatMap(settingsBaseUrl),
        Effect.orElseSucceed(() => null),
      )
    const refresh = Effect.fn("AgentConfigs.refresh")(function* (dirs: ReadonlyArray<string> = []) {
      const all = [...new Set([...(yield* repo.list).map((c) => c.config_dir), ...dirs])]
      yield* Ref.set(urls, new Map(yield* Effect.forEach(all, (dir) => Effect.map(readUrl(dir), (url) => [dir, url] as const), { concurrency: 8 })))
    })
    const wire = (row: AgentConfigRow) => Effect.map(Ref.get(urls), (known) => toWire(row, known))
    const listWire = Effect.gen(function* () {
      const known = yield* Ref.get(urls)
      return (yield* repo.list).map((row) => toWire(row, known))
    })
    const emitChanged = Effect.gen(function* () {
      yield* events.emit({ type: "profiles_changed", profiles: yield* profiles.list, configs: yield* listWire })
    })
    const newId = Effect.map(random.uuidV4(), (id) => AgentConfigId.make(id)).pipe(Effect.orDie)
    const insert = (columns: AgentConfigColumns) =>
      Effect.gen(function* () {
        const id = yield* newId
        yield* repo.insert(id, yield* nowTimestamp, columns)
        return id
      })
    const getRow = (id: AgentConfigId) =>
      Effect.flatMap(repo.get(id), Option.match({ onNone: () => Effect.fail(new AgentConfigNotFound({ id })), onSome: Effect.succeed }))

    const create = Effect.fn("AgentConfigs.create")(function* (input: NewAgentConfig) {
      const name = input.name.trim()
      if (name === "") return yield* new Invalid({ field: "name", reason: "name is required" })
      const agent = input.agent ?? "claude"
      const proxy = yield* checkProxyFields(input)
      if (agent !== "claude" && Object.values(proxy).some((v) => v !== null))
        return yield* new Invalid({ field: "api_url", reason: "a proxy is for Claude Code configs" })
      const command = commandColumn(input.command).command ?? null
      if (agent !== "acp" && command !== null) return yield* new Invalid({ field: "command", reason: "a command line is for ACP agent configs" })
      const configDir = input.config_dir?.trim() ?? ""
      yield* refresh([configDir])
      return yield* db.tx(
        Effect.gen(function* () {
          const id = yield* insert({ name, config_dir: configDir, agent, command, ...proxy })
          yield* emitChanged
          return yield* wire(yield* getRow(id).pipe(Effect.orDie))
        }),
      )
    })

    const update = Effect.fn("AgentConfigs.update")(function* (id: AgentConfigId, patch: AgentConfigPatch) {
      const columns: AgentConfigColumns = {
        ...(patch.name === undefined ? {} : { name: patch.name.trim() }),
        ...(patch.config_dir === undefined ? {} : { config_dir: patch.config_dir.trim() }),
        ...(patch.agent === undefined ? {} : { agent: patch.agent }),
        ...commandColumn(patch.command),
        ...(patch.show_usage === undefined ? {} : { show_usage: patch.show_usage }),
        ...(patch.restart_window === undefined ? {} : { restart_window: patch.restart_window }),
        ...(yield* checkProxyFields(patch)),
      }
      if (columns.name === "") return yield* new Invalid({ field: "name", reason: "name is required" })
      yield* refresh(columns.config_dir === undefined ? [] : [columns.config_dir])
      return yield* db.tx(
        Effect.gen(function* () {
          const current = yield* getRow(id)
          const agent = columns.agent ?? current.agent
          const url = columns.api_url === undefined ? current.api_url : columns.api_url
          if (agent !== "claude" && url !== null)
            return yield* new Invalid({ field: "agent", reason: "a proxy is for Claude Code configs; clear api_url first" })
          if (agent !== "acp" && columns.command != null) return yield* new Invalid({ field: "command", reason: "a command line is for ACP agent configs" })
          if (agent !== current.agent && (yield* repo.sessions(id)) > 0)
            return yield* new Conflict({ reason: "has_session", detail: "threads have conversations in this config; add another config for the other agent" })
          yield* repo.update(id, agent !== "acp" && current.command !== null ? { ...columns, command: null } : columns)
          yield* emitChanged
          return yield* wire(yield* getRow(id))
        }),
      )
    })

    const remove = Effect.fn("AgentConfigs.delete")(function* (id: AgentConfigId) {
      yield* refresh()
      const [before, after] = yield* db.tx(
        Effect.gen(function* () {
          yield* getRow(id)
          yield* refuseWhileRunning(yield* repo.running(id), () => "agents are running with this config; stop them first")
          const was = yield* profiles.list
          yield* repo.delete(id)
          yield* emitChanged
          return [was, yield* profiles.list] as const
        }),
      )
      for (const p of after) {
        const was = before.find((b) => b.id === p.id)
        if (was !== undefined) yield* threadRepick.repick(p.id, startsChanged(was, p))
      }
    })

    const forDir = (name: string, dir: string) =>
      Effect.flatMap(repo.byDir(dir), Option.match({ onSome: Effect.succeed, onNone: () => insert({ name, config_dir: dir.trim(), agent: "claude" }) }))

    return { list: Effect.andThen(refresh(), listWire), create, update, delete: remove, refresh, emitChanged, forDir }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
