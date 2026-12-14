import { Clock, Context, Effect, Equal, FileSystem, Layer, Option, Path, Redacted, Ref, Schema } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"
import type { HttpClientResponse } from "effect/http"
import type { AgentConfigId, Timestamp, Usage as UsageData, UsageAccount, UsageLimit } from "@huntaway/contracts"
import { isAntigravity } from "@huntaway/shared"
import { nowTimestamp } from "../platform/columns.ts"
import { Events } from "../platform/Events.ts"
import { JsonUnknown } from "../platform/json.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { expandTilde } from "../settings/Folders.ts"
import { AgentConfigRepo } from "./AgentConfigRepo.ts"
import type { AgentConfigRow } from "./AgentConfigRepo.ts"
import { settingsBaseUrl } from "./AgentConfigs.ts"
import { makeClaudeLogins } from "./claudeLogin.ts"
import { codexOutUntil, field, mergeLimits, parseLimits, parseTime, poolLimits, readRateLimit } from "./usage/limits.ts"

const USAGE_URL = "https://api.anthropic.com/api/oauth/usage"
const BETA = "oauth-2025-04-20"
export const MAX_AGE_MS = 4 * 60_000
export const MIN_GAP_MS = 30_000
const REQUEST_TIMEOUT = "10 seconds"

class FetchFailed extends Schema.TaggedError<FetchFailed, { readonly brand: unique symbol }>()("FetchFailed", { reason: Schema.String }) {}
export type SessionReset = { readonly _tag: "None" } | { readonly _tag: "Unknown" } | { readonly _tag: "At"; readonly at: number }
interface Entry {
  readonly usage: UsageData
  readonly fetched: number | null
}
interface Fetched {
  readonly plan: string | null
  readonly limits: ReadonlyArray<UsageLimit>
  readonly accounts: ReadonlyArray<UsageAccount> | null
}

export type LimitsReader = (
  config: AgentConfigRow,
) => Effect.Effect<{ readonly plan: string | null; readonly limits: ReadonlyArray<UsageLimit> }, { readonly reason: string }>

const timed = <A, R>(effect: Effect.Effect<A, { readonly message: string }, R>, failed: (reason: string) => string) =>
  effect.pipe(
    Effect.mapError((e) => new FetchFailed({ reason: failed(e.message) })),
    Effect.timeoutOrElse({ duration: REQUEST_TIMEOUT, orElse: () => Effect.fail(new FetchFailed({ reason: failed("timed out") })) }),
  )
const bodyText = (res: HttpClientResponse.HttpClientResponse) => res.text.pipe(Effect.orElseSucceed(() => ""))
const empty = (config: AgentConfigId): UsageData => ({
  config_id: config,
  limits: [],
  plan: null,
  updated_at: null,
  error: null,
  out_until: null,
  accounts: null,
})
const limitsKnown = (row: AgentConfigRow) => row.agent !== "acp" || isAntigravity(row)
const usageShown = (row: AgentConfigRow) => row.show_usage && limitsKnown(row)
const sameLimit = (a: UsageLimit, b: UsageLimit | undefined) =>
  b !== undefined && a.id === b.id && a.label === b.label && a.percent === b.percent && a.resets_at === b.resets_at
const decodeJson = Schema.decodeUnknownEffect(JsonUnknown)
const errorMessage = (text: string) =>
  decodeJson(text).pipe(
    Effect.map((v) => {
      const m = field(field(v, "error"), "message")
      return typeof m === "string" ? m : null
    }),
    Effect.orElseSucceed(() => null),
  )

export class Usage extends Context.Service<Usage>()("huntaway-server/profiles/Usage", {
  make: Effect.gen(function* () {
    const repo = yield* AgentConfigRepo
    const events = yield* Events
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const server = yield* ServerConfig
    const client = yield* HttpClient.HttpClient
    const logins = yield* makeClaudeLogins
    const state = yield* Ref.make<ReadonlyMap<string, Entry>>(new Map())
    const readers = yield* Ref.make<ReadonlyMap<string, LimitsReader>>(new Map())

    const entryOf = (config: AgentConfigId) => Effect.map(Ref.get(state), (m) => m.get(config) ?? null)
    const change = (config: AgentConfigId, f: (entry: Entry) => Entry | null) =>
      Ref.modify(state, (m): readonly [UsageData | null, ReadonlyMap<string, Entry>] => {
        const next = f(m.get(config) ?? { usage: empty(config), fetched: null })
        return next === null ? [null, m] : [next.usage, new Map([...m, [config, next]])]
      })

    const folder = (row: AgentConfigRow) => expandTilde(row.config_dir.trim() === "" ? "~/.claude" : row.config_dir, server.home)

    const proxyOf = (row: AgentConfigRow): Effect.Effect<string | null> => {
      if (row.agent !== "claude") return Effect.succeed(null)
      if (row.api_url !== null && row.api_url.trim() !== "") return Effect.succeed(row.api_url)
      return fs.readFileString(path.join(folder(row), "settings.json")).pipe(
        Effect.flatMap(settingsBaseUrl),
        Effect.orElseSucceed(() => null),
      )
    }

    const fetchClaude = Effect.fnUntraced(function* (row: AgentConfigRow) {
      const dir = folder(row)
      const login = logins.of(row)
      const raw = yield* login.read
      if (raw === null) {
        const why = yield* fs.exists(login.file).pipe(Effect.orElseSucceed(() => false))
        return yield* new FetchFailed({ reason: why ? `Can't read ${login.file}` : `No Claude login in ${dir}` })
      }
      const creds = yield* decodeJson(raw).pipe(Effect.mapError((e) => new FetchFailed({ reason: `Can't parse ${login.file}: ${e.message}` })))
      const oauth = field(creds, "claudeAiOauth")
      if (oauth === undefined || oauth === null) return yield* new FetchFailed({ reason: "Not signed in with a Claude subscription" })
      const token = field(oauth, "accessToken")
      if (typeof token !== "string") return yield* new FetchFailed({ reason: `Can't parse ${login.file}: missing field \`accessToken\`` })
      const expires = field(oauth, "expiresAt")
      if (typeof expires === "number" && Number.isInteger(expires) && expires <= (yield* Clock.currentTimeMillis))
        return yield* new FetchFailed({ reason: "Login expired; it refreshes on this config's next agent run" })
      const res = yield* timed(
        client.execute(HttpClientRequest.get(USAGE_URL, { headers: { authorization: `Bearer ${token}`, "anthropic-beta": BETA } })),
        (why) => `Usage request failed: ${why}`,
      )
      if (res.status < 200 || res.status >= 300) {
        const msg = yield* errorMessage(yield* bodyText(res))
        return yield* new FetchFailed({ reason: `Usage request failed (${res.status})${msg !== null ? `: ${msg}` : ""}` })
      }
      const v = yield* res.json.pipe(Effect.mapError((e) => new FetchFailed({ reason: `Bad usage response: ${e.message}` })))
      const plan = field(oauth, "subscriptionType")
      return { plan: typeof plan === "string" ? plan : null, limits: parseLimits(v), accounts: null }
    })

    const proxyJson = Effect.fnUntraced(function* (url: string, key: string, json?: unknown) {
      const base = json === undefined ? HttpClientRequest.get(url) : HttpClientRequest.bodyJsonUnsafe(HttpClientRequest.post(url), json)
      const res = yield* timed(client.execute(HttpClientRequest.setHeaders(base, { authorization: `Bearer ${key}` })), (why) => `Proxy request failed: ${why}`)
      const body = yield* bodyText(res)
      const v = yield* decodeJson(body).pipe(Effect.orElseSucceed(() => null))
      if (res.status < 200 || res.status >= 300) {
        const error = field(v, "error")
        const msg = typeof error === "string" ? error : Array.from(body).slice(0, 200).join("")
        const hint = msg.includes("remote management disabled") ? " (set management.allow-remote: true in its config.yaml)" : ""
        return yield* new FetchFailed({ reason: `Proxy request failed (${res.status}): ${msg}${hint}` })
      }
      if (v === null) return yield* new FetchFailed({ reason: "Bad response from the proxy" })
      return v
    })

    const accountUsage = Effect.fnUntraced(function* (base: string, key: string, cred: unknown) {
      const text = (k: string) => {
        const v = field(cred, k)
        return typeof v === "string" && v.trim() !== "" ? v.trim() : null
      }
      const name = text("email") ?? text("label") ?? text("name") ?? "Claude account"
      const ai = field(cred, "auth_index")
      const index = typeof ai === "string" ? ai : typeof ai === "number" || typeof ai === "boolean" ? String(ai) : "null"
      const body = { auth_index: index, method: "GET", url: USAGE_URL, header: { Authorization: "Bearer $TOKEN$", "anthropic-beta": BETA } }
      const answer = yield* proxyJson(`${base}/requests/api-call`, key, body).pipe(
        Effect.flatMap(
          Effect.fnUntraced(function* (r: unknown) {
            const status = field(r, "status_code")
            const b = field(r, "body")
            const t = typeof b === "string" ? b : ""
            if (status === 200)
              return yield* decodeJson(t).pipe(
                Effect.map(parseLimits),
                Effect.mapError((e) => new FetchFailed({ reason: `Bad usage response: ${e.message}` })),
              )
            const msg = yield* errorMessage(t)
            return yield* new FetchFailed({
              reason: `Usage request failed (${typeof status === "number" ? String(status) : "null"})${msg !== null ? `: ${msg}` : ""}`,
            })
          }),
        ),
        Effect.result,
      )
      let error = answer._tag === "Failure" ? answer.failure.reason : null
      if (field(cred, "unavailable") === true && error === null) {
        const m = text("status_message")
        error = m !== null ? `Unavailable: ${m}` : "Unavailable"
      }
      return { name, limits: answer._tag === "Success" ? answer.success : [], error } satisfies UsageAccount
    })

    const fetchProxy = Effect.fnUntraced(function* (row: AgentConfigRow, url: string) {
      const keys = yield* repo.keys(row.id)
      const key = keys.management_key === null ? "" : Redacted.value(keys.management_key)
      if (key.trim() === "") return yield* new FetchFailed({ reason: "Add the proxy's management key to this config to see its accounts' usage" })
      const base = `${url.replace(/\/+$/, "")}/v8/management`
      const files = field(yield* proxyJson(`${base}/credentials`, key), "files")
      const claude = (Array.isArray(files) ? files : []).filter((c) => field(c, "provider") === "claude" && field(c, "disabled") !== true)
      const accounts = yield* Effect.forEach(claude, (c) => accountUsage(base, key, c), { concurrency: "unbounded" })
      return { plan: `${accounts.length} account${accounts.length === 1 ? "" : "s"}`, limits: poolLimits(accounts), accounts }
    })

    const fetchAsked = (row: AgentConfigRow): Effect.Effect<Fetched, FetchFailed> =>
      Effect.flatMap(Ref.get(readers), (all) => {
        const read = all.get(row.agent)
        return read === undefined
          ? Effect.fail(new FetchFailed({ reason: `${row.agent === "codex" ? "Codex" : "Antigravity"}'s usage can't be read here` }))
          : read(row).pipe(
              Effect.map((got): Fetched => ({ plan: got.plan, limits: got.limits, accounts: null })),
              Effect.mapError((e) => new FetchFailed({ reason: e.reason })),
            )
      })

    const refreshRow = Effect.fnUntraced(function* (row: AgentConfigRow) {
      if (!limitsKnown(row)) return false
      const url = yield* proxyOf(row)
      const fetch: Effect.Effect<Fetched, FetchFailed> = url !== null ? fetchProxy(row, url) : row.agent === "claude" ? fetchClaude(row) : fetchAsked(row)
      const result = yield* Effect.result(fetch)
      const now = yield* Clock.currentTimeMillis
      const at = yield* nowTimestamp
      const before = (yield* entryOf(row.id))?.usage ?? null
      const after = yield* change(row.id, ({ usage }) =>
        result._tag === "Success"
          ? {
              usage: {
                ...usage,
                limits: row.agent === "acp" ? result.success.limits : mergeLimits([], result.success.limits),
                plan: result.success.plan,
                accounts: result.success.accounts,
                updated_at: at,
                error: null,
              },
              fetched: now,
            }
          : { usage: { ...usage, error: result.failure.reason }, fetched: now },
      )
      if (after !== null && !Equal.equals(after, before)) yield* events.emit({ type: "usage", usage: after })
      if (result._tag === "Failure") yield* Effect.logDebug(`usage: config=${row.id} fetch failed: ${result.failure.reason}`)
      return result._tag === "Success"
    })

    const refresh = Effect.fn("Usage.refresh")(function* (config: AgentConfigId) {
      const row = yield* repo.get(config)
      return Option.isNone(row) ? false : yield* refreshRow(row.value)
    })

    const list = Effect.fn("Usage.list")(function* (refreshAsked: boolean) {
      const configs = (yield* repo.list).filter(usageShown)
      const now = yield* Clock.currentTimeMillis
      const known = yield* Ref.get(state)
      const due = configs.filter((c) => {
        const fetched = known.get(c.id)?.fetched ?? null
        return fetched === null || now - fetched >= (refreshAsked ? MIN_GAP_MS : MAX_AGE_MS)
      })
      yield* Effect.forEach(due, refreshRow, { concurrency: "unbounded", discard: true })
      const after = yield* Ref.get(state)
      return configs.map((c) => after.get(c.id)?.usage ?? empty(c.id))
    })

    const snapshot = Effect.gen(function* () {
      const configs = yield* repo.list
      const known = yield* Ref.get(state)
      return configs.flatMap((c) => {
        const usage = known.get(c.id)?.usage
        return usage !== undefined ? [usage] : usageShown(c) ? [empty(c.id)] : []
      })
    }).pipe(Effect.withSpan("Usage.snapshot"))

    const setOut = (config: AgentConfigId, until: Timestamp | null) =>
      Effect.gen(function* () {
        const have = yield* entryOf(config)
        if (until === null && (have === null || have.usage.out_until === null)) return
        const changed = yield* change(config, (e) => (e.usage.out_until === until ? null : { ...e, usage: { ...e.usage, out_until: until } }))
        if (changed !== null) yield* events.emit({ type: "usage", usage: changed })
      })

    const setLimits = Effect.fn("Usage.setLimits")(function* (config: AgentConfigId, limits: ReadonlyArray<UsageLimit>, plan: string | null) {
      if (limits.length === 0) return
      const at = yield* nowTimestamp
      const changed = yield* change(config, (e) => {
        const merged = mergeLimits(e.usage.limits, limits)
        const nextPlan = plan ?? e.usage.plan
        const same = nextPlan === e.usage.plan && merged.length === e.usage.limits.length && merged.every((l, i) => sameLimit(l, e.usage.limits[i]))
        return same ? null : { ...e, usage: { ...e.usage, limits: merged, plan: nextPlan, updated_at: at } }
      })
      if (changed !== null) yield* events.emit({ type: "usage", usage: changed })
    })

    const onRateLimit = Effect.fn("Usage.onRateLimit")(function* (config: AgentConfigId, line: unknown) {
      const said = readRateLimit(line)
      if (said.out._tag === "Out") yield* setOut(config, said.out.until)
      else if (said.out._tag === "Allowed") yield* setOut(config, null)
      const row = yield* repo.get(config)
      if (!(Option.isSome(row) && (yield* proxyOf(row.value)) !== null)) yield* setLimits(config, said.limits, null)
    })

    const codexRefused = Effect.fn("Usage.codexRefused")(function* (config: AgentConfigId) {
      const until = codexOutUntil((yield* entryOf(config))?.usage.limits ?? [])
      if (until !== null) yield* setOut(config, until)
    })

    const outUntil = Effect.fn("Usage.outUntil")(function* (config: AgentConfigId) {
      const until = (yield* entryOf(config))?.usage.out_until ?? null
      if (until === null) return null
      const t = parseTime(until)
      return t !== null && t > (yield* Clock.currentTimeMillis) ? until : null
    })

    const sessionReset = Effect.fn("Usage.sessionReset")(function* (config: AgentConfigId): Effect.fn.Return<SessionReset> {
      const limit = (yield* entryOf(config))?.usage.limits.find((l) => l.id === "session")
      if (limit === undefined) return { _tag: "None" }
      const at = limit.resets_at !== null ? parseTime(limit.resets_at) : null
      return at === null ? { _tag: "Unknown" } : { _tag: "At", at }
    })

    return {
      list,
      snapshot,
      refresh,
      onRateLimit,
      setLimits,
      codexRefused,
      outUntil,
      sessionReset,
      proxy: (config: AgentConfigId) => Effect.flatMap(repo.get(config), Option.match({ onNone: () => Effect.succeed(null), onSome: proxyOf })),
      get: (config: AgentConfigId) => Effect.map(entryOf(config), (e) => e?.usage ?? null),
      provideLimits: (agent: "codex" | "acp", read: LimitsReader) => Ref.update(readers, (all) => new Map([...all, [agent, read]])),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
