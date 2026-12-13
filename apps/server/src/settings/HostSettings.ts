import { Context, Effect, Layer, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { EXPERIMENTS, experimentKey, HostEffort, HostRole, ImageGenerator, Invalid, LinkId, PermissionMode, TerminalTool } from "@huntaway/contracts"
import type { HostSettings as Settings, HostSettingsPatch } from "@huntaway/contracts"
import { JsonColumn, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { checkSocksProxy } from "../platform/socks.ts"
import { SettingsRepo } from "./SettingsRepo.ts"

const KEY = {
  default_model: "default_model",
  default_effort: "default_effort",
  default_permission_mode: "default_permission_mode",
  image_generator: "image_generator",
  scratch_host: "scratch_host",
  terminal_tools: "terminal_tools",
  public_url: "public_url",
  socks_proxy: "socks_proxy",
  release_prereleases: "release_prereleases",
  settings_sync: "settings_sync",
  role: "host_role",
} as const

const TerminalTools = JsonColumn(Schema.Array(TerminalTool), [])
const validToolId = (id: string) => id.length > 0 && id.length <= 32 && /^[A-Za-z0-9_-]+$/.test(id)

export const checkTerminalTools = (
  given: NonNullable<HostSettingsPatch["terminal_tools"]>,
  newId: Effect.Effect<string>,
): Effect.Effect<ReadonlyArray<TerminalTool>, Invalid> =>
  Effect.gen(function* () {
    const out: Array<TerminalTool> = []
    for (const tool of given) {
      const name = tool.name.trim()
      const command = tool.command.trim()
      if (name === "" || command === "") return yield* new Invalid({ field: "terminal_tools", reason: "each terminal tool needs a name and a command" })
      const asked = tool.id?.trim() ?? ""
      out.push({ id: validToolId(asked) && !out.some((t) => t.id === asked) ? asked : yield* newId, name, command })
    }
    return out
  })

export const checkPublicUrl = (given: string): Effect.Effect<string | null, Invalid> => {
  const url = given.trim().replace(/\/+$/, "")
  if (url === "") return Effect.succeed(null)
  if (!(url.startsWith("https://") || url.startsWith("http://")) || /\s/u.test(url) || new TextEncoder().encode(url).length > 500)
    return Effect.fail(new Invalid({ field: "public_url", reason: "public_url must be an http(s) URL, like https://board.example.com" }))
  return Effect.succeed(url)
}

const pick = <S extends Schema.Codec<unknown, unknown>>(schema: S, value: unknown): S["Type"] | null =>
  Option.getOrNull(Schema.decodeUnknownOption(schema)(value))

export class HostSettings extends Context.Service<HostSettings>()("huntaway-server/settings/HostSettings", {
  make: Effect.gen(function* () {
    const repo = yield* SettingsRepo
    const db = yield* Db
    const events = yield* Events
    const random = yield* SecureRandom.SecureRandom

    const get: Effect.Effect<Settings> = Effect.map(repo.all, (rows) => {
      const text = (key: string) => rows.get(key) ?? null
      return {
        default_model: text(KEY.default_model),
        default_effort: pick(HostEffort, text(KEY.default_effort)),
        default_permission_mode: pick(PermissionMode, text(KEY.default_permission_mode)),
        image_generator: pick(ImageGenerator, text(KEY.image_generator)),
        scratch_host: pick(LinkId, text(KEY.scratch_host)),
        terminal_tools: Option.getOrElse(Schema.decodeOption(TerminalTools)(text(KEY.terminal_tools)), () => []),
        public_url: text(KEY.public_url),
        release_prereleases: text(KEY.release_prereleases) === "true",
        socks_proxy: text(KEY.socks_proxy),
        settings_sync: text(KEY.settings_sync) !== "false",
        experiments: EXPERIMENTS.flatMap((e) => (text(experimentKey(e.id)) === "true" ? [e.id] : [])),
        role: pick(HostRole, text(KEY.role)) ?? "projects",
      }
    })

    const update = Effect.fn("HostSettings.update")(function* (patch: HostSettingsPatch) {
      if (patch.scratch_host != null && patch.scratch_host.trim() !== "" && !(yield* repo.linkExists(patch.scratch_host.trim())))
        return yield* new Invalid({ field: "scratch_host", reason: "scratch_host must be a linked host" })
      const publicUrl = patch.public_url == null ? patch.public_url : yield* checkPublicUrl(patch.public_url)
      const socksProxy = patch.socks_proxy == null ? patch.socks_proxy : yield* checkSocksProxy(patch.socks_proxy)
      const newId = Effect.map(random.uuidV4(), (id) => id.slice(0, 8)).pipe(Effect.orDie)
      const tools = patch.terminal_tools === undefined ? undefined : yield* checkTerminalTools(patch.terminal_tools, newId)
      const toolsText = tools === undefined ? undefined : tools.length === 0 ? null : yield* toJson(tools)
      return yield* db.tx(
        Effect.gen(function* () {
          const strings = {
            [KEY.default_model]: patch.default_model,
            [KEY.default_effort]: patch.default_effort,
            [KEY.default_permission_mode]: patch.default_permission_mode,
            [KEY.image_generator]: patch.image_generator,
            [KEY.scratch_host]: patch.scratch_host,
            [KEY.public_url]: publicUrl,
            [KEY.socks_proxy]: socksProxy,
            [KEY.terminal_tools]: toolsText,
          }
          for (const [key, value] of Object.entries(strings)) if (value !== undefined) yield* repo.set(key, value)
          if (patch.release_prereleases !== undefined) yield* repo.set(KEY.release_prereleases, patch.release_prereleases ? "true" : null)
          if (patch.settings_sync !== undefined) yield* repo.set(KEY.settings_sync, patch.settings_sync ? null : "false")
          if (patch.role !== undefined) yield* repo.set(KEY.role, patch.role === "access" ? "access" : null)
          const on = patch.experiments
          if (on !== undefined) for (const e of EXPERIMENTS) yield* repo.set(experimentKey(e.id), on.includes(e.id) ? "true" : null)
          const settings = yield* get
          yield* events.emit({ type: "settings_changed", settings })
          return settings
        }),
      )
    })

    return { get, update }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
