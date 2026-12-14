import { Clock, Context, DateTime, Effect, Layer, Ref, Result, Schedule } from "effect"
import type { AgentConfigId } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { Usage } from "../profiles/Usage.ts"
import type { SessionReset } from "../profiles/Usage.ts"
import { field, showsFiveHour } from "../profiles/usage/limits.ts"
import { parseJson } from "./adapterSupport.ts"
import { CodexQueries } from "./CodexQueries.ts"
import { SideCalls } from "./SideCalls.ts"
import { spentFromClaudeStream } from "./tokens/calls.ts"
import { WindowPrompt } from "./WindowPrompt.ts"

export const TICK = "30 seconds"
const GRACE_MS = 60_000
const RETRY_MS = 5 * 60_000
const MAX_RETRY_MS = 60 * 60_000
const CODEX_WINDOW_SYSTEM = "Reply with only the word OK."
const CODEX_WINDOW_PROMPT = "OK"

export interface Watch {
  readonly fetched: boolean
  readonly has_window: boolean
  readonly no_window: boolean
  readonly failures: number
  readonly retry_at: number | null
}

export const newWatch: Watch = { fetched: false, has_window: false, no_window: false, failures: 0, retry_at: null }

export type Window = { readonly _tag: "None" } | { readonly _tag: "Open"; readonly at: number } | { readonly _tag: "Ended" }

export const windowOf = (reset: SessionReset, w: Watch, now: number): readonly [Window, Watch] => {
  const watch = reset._tag === "None" || w.has_window ? w : { ...w, has_window: true }
  if (!watch.has_window || watch.no_window) return [{ _tag: "None" }, watch]
  return reset._tag === "At" && reset.at + GRACE_MS > now ? [{ _tag: "Open", at: reset.at }, watch] : [{ _tag: "Ended" }, watch]
}

export class UsageWindow extends Context.Service<UsageWindow>()("huntaway-server/agents/UsageWindow", {
  make: Effect.gen(function* () {
    const repo = yield* AgentConfigRepo
    const usage = yield* Usage
    const prompt = yield* WindowPrompt
    const sideCalls = yield* SideCalls
    const codex = yield* CodexQueries
    const dataDir = yield* DataDir
    const watches = yield* Ref.make<ReadonlyMap<string, Watch>>(new Map())

    const readOutput = Effect.fnUntraced(function* (config: AgentConfigId, stdout: string) {
      let reported: boolean | null = null
      for (const l of stdout.split("\n")) {
        const v = parseJson(l)
        if (v === undefined || field(v, "type") !== "rate_limit_event") continue
        yield* usage.onRateLimit(config, v)
        const shows = showsFiveHour(v)
        if (shows !== null) reported = reported === true || shows
      }
      return reported
    })

    const ping = Effect.fnUntraced(function* (c: AgentConfigRow) {
      if (c.agent === "codex") {
        const answer = yield* codex.title(c, dataDir.root, CODEX_WINDOW_SYSTEM, CODEX_WINDOW_PROMPT)
        if (answer.spent !== null) yield* sideCalls.record("window", null, c.id, answer.spent)
        if (Result.isFailure(answer.reply)) return yield* Effect.fail(answer.reply.failure)
        return null
      }
      const out = yield* prompt.send(c).pipe(Effect.mapError((e) => e.reason))
      const spent = spentFromClaudeStream(out.stdout)
      if (spent !== null) yield* sideCalls.record("window", null, c.id, spent)
      const reported = yield* readOutput(c.id, out.stdout)
      if (out.error !== null) return yield* Effect.fail(out.error)
      return reported
    })

    const check = Effect.fnUntraced(function* (c: AgentConfigRow, start: Watch, now: number) {
      let w = start
      const window = Effect.map(usage.sessionReset(c.id), (reset) => {
        const [win, next] = windowOf(reset, w, now)
        w = next
        return win
      })
      if (w.retry_at !== null && w.retry_at > now) return w
      if (!w.fetched) {
        w = { ...w, fetched: true }
        yield* usage.refresh(c.id)
      }
      if ((yield* window)._tag !== "Ended" || (yield* usage.outUntil(c.id)) !== null) return w
      yield* usage.refresh(c.id)
      if ((yield* window)._tag !== "Ended") return w
      const result = yield* Effect.result(ping(c))
      const shown = (yield* usage.refresh(c.id)) ? (yield* usage.sessionReset(c.id))._tag !== "None" : null
      if (result._tag === "Success" && (result.success !== null ? !result.success && shown !== true : c.agent === "codex" && shown === false)) {
        yield* Effect.logInfo(`window: config=${c.name} not restarting its 5-hour window: its plan doesn't have one`)
        return { ...w, no_window: true }
      }
      const after = yield* window
      if (result._tag === "Success" && after._tag === "Open") {
        yield* Effect.logInfo(`window: config=${c.name} started the next 5-hour window, until ${DateTime.formatIso(DateTime.makeUnsafe(after.at))}`)
        return { ...w, failures: 0, retry_at: null }
      }
      const wait = Math.min(RETRY_MS * 2 ** Math.min(w.failures, 4), MAX_RETRY_MS)
      const why = result._tag === "Failure" ? result.failure : "no window is running after it"
      yield* Effect.logWarning(`window: config=${c.name} restarting the 5-hour window failed (${why}); trying again in ${Math.floor(wait / 60_000)} minutes`)
      return { ...w, failures: w.failures + 1, retry_at: now + wait }
    })

    const tick = Effect.gen(function* () {
      const configs: Array<AgentConfigRow> = []
      for (const c of yield* repo.list) if (c.restart_window && c.agent !== "acp" && (yield* usage.proxy(c.id)) === null) configs.push(c)
      yield* Ref.update(watches, (m) => new Map([...m].filter(([id]) => configs.some((c) => c.id === id))))
      for (const c of configs) {
        const w = (yield* Ref.get(watches)).get(c.id) ?? newWatch
        const next = yield* check(c, w, yield* Clock.currentTimeMillis)
        yield* Ref.update(watches, (m) => new Map([...m, [c.id, next]]))
      }
    }).pipe(
      Effect.catchCause((cause) => Effect.logWarning("window: restarting 5-hour windows", cause)),
      Effect.withSpan("UsageWindow.tick"),
    )

    return {
      tick,
      watch: (config: AgentConfigId) => Effect.map(Ref.get(watches), (m) => m.get(config) ?? null),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)

  static readonly loop = Layer.effectDiscard(
    Effect.gen(function* () {
      const window = yield* UsageWindow
      yield* window.tick.pipe(Effect.repeat(Schedule.spaced(TICK)), Effect.forkScoped)
    }),
  )
}
