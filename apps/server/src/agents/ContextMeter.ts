import { Context, DateTime, Effect, HashMap, Layer, Option, Ref } from "effect"
import { SecureRandom } from "effect/crypto"
import { Timestamp } from "@huntaway/contracts"
import type { Context as TaskContext, RunId, TaskId } from "@huntaway/contracts"
import { toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { isRecord, parseJson } from "./adapterSupport.ts"
import type { AssistantLine, ControlResponseLine, ResultLine } from "./claude/lines.ts"
import { ContextStatsRepo } from "./ContextStatsRepo.ts"
import { field } from "./tokens/counts.ts"

const REQUEST_PREFIX = "context-"

export interface RunRef {
  readonly id: RunId
  readonly task_id: TaskId
  readonly kind: "prompt" | "compact" | "review"
  readonly created_at: Timestamp
}

export interface CompactInfo {
  readonly trigger?: string | null | undefined
  readonly pre_tokens?: number | null | undefined
  readonly post_tokens?: number | null | undefined
  readonly duration_ms?: number | null | undefined
}

export interface ContextView {
  readonly context: TaskContext | null
  readonly detail: unknown
}

const u64 = (v: unknown): number | null => (typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : null)
const i64 = (v: unknown): number | null => (typeof v === "number" && Number.isInteger(v) ? v : null)
const fresh = (at: Timestamp): TaskContext => ({ tokens: 0, max_tokens: null, compact_at: null, model: null, updated_at: at, detail_at: null })

const withFields = (base: TaskContext, over: Partial<TaskContext>): TaskContext => ({
  tokens: over.tokens ?? base.tokens,
  max_tokens: over.max_tokens === undefined ? base.max_tokens : over.max_tokens,
  compact_at: over.compact_at === undefined ? base.compact_at : over.compact_at,
  model: over.model === undefined ? base.model : over.model,
  updated_at: over.updated_at ?? base.updated_at,
  detail_at: over.detail_at === undefined ? base.detail_at : over.detail_at,
})

export class ContextMeter extends Context.Service<ContextMeter>()("huntaway-server/agents/ContextMeter", {
  make: Effect.gen(function* () {
    const repo = yield* ContextStatsRepo
    const tasks = yield* TaskRepo
    const db = yield* Db
    const events = yield* Events
    const readers = yield* ThreadReaders
    const random = yield* SecureRandom.SecureRandom

    const now = Effect.map(DateTime.now, (t) => Timestamp.make(DateTime.formatIso(t)))
    const noted = yield* Ref.make(HashMap.empty<TaskId, { readonly run: RunId; readonly tokens: number }>())
    const forget = (task: TaskId) => Ref.update(noted, HashMap.remove(task))
    const current = (task: TaskId) => Effect.map(tasks.get(task), (t) => t?.context ?? null)

    const save = Effect.fnUntraced(function* (task: TaskId, ctx: TaskContext | null, detail?: string | null) {
      yield* forget(task)
      const at = yield* now
      yield* db.tx(
        Effect.gen(function* () {
          if ((yield* tasks.get(task)) === null) return
          yield* tasks.write(task, { context: ctx }, at)
          if (detail !== undefined) yield* repo.setDetail(task, detail)
          const after = yield* tasks.get(task)
          if (after !== null) yield* events.emit({ type: "task", task: after })
        }),
      )
    })

    const setTokens = Effect.fnUntraced(function* (task: TaskId, tokens: number, maxTokens: number | null) {
      const old = yield* current(task)
      const at = yield* now
      const ctx = withFields(old ?? fresh(at), { tokens, max_tokens: maxTokens ?? old?.max_tokens ?? null })
      if (old !== null && old.tokens === ctx.tokens && old.max_tokens === ctx.max_tokens) return
      yield* save(task, withFields(ctx, { updated_at: at }))
    })

    const onAssistant = Effect.fnUntraced(function* (run: RunRef, line: AssistantLine) {
      if (line.parent_tool_use_id != null || !isRecord(line.message.usage) || line.message.model?.startsWith("<") === true) return
      const u = line.message.usage
      const tokens = (u64(u["input_tokens"]) ?? 0) + (u64(u["cache_creation_input_tokens"]) ?? 0) + (u64(u["cache_read_input_tokens"]) ?? 0)
      if (tokens === 0) return
      const last = HashMap.get(yield* Ref.get(noted), run.task_id)
      if (Option.isSome(last) && last.value.run === run.id && last.value.tokens === tokens) return
      yield* repo.turnUsage(run.id, tokens)
      yield* setTokens(run.task_id, tokens, null)
      yield* Ref.update(noted, HashMap.set(run.task_id, { run: run.id, tokens }))
    })

    const onCodexUsage = Effect.fnUntraced(function* (run: RunRef, params: unknown) {
      const session = (yield* tasks.get(run.task_id))?.session_id ?? null
      const thread = field(params, "threadId")
      if (typeof thread === "string" && session !== null && session !== thread) return
      const usage = field(params, "tokenUsage")
      const tokens = u64(field(field(usage, "last"), "totalTokens"))
      if (tokens === null) return
      yield* repo.turnUsage(run.id, tokens)
      yield* setTokens(run.task_id, tokens, u64(field(usage, "modelContextWindow")))
    })

    const onCompacted = Effect.fnUntraced(function* (run: RunRef, meta: CompactInfo | null | undefined) {
      const before = yield* current(run.task_id)
      const source =
        meta?.trigger === "auto"
          ? ("auto" as const)
          : run.kind === "compact" && !(yield* readers.userMessagedSince(run.task_id, run.created_at))
            ? ("idle" as const)
            : ("user" as const)
      yield* repo.insertCompaction({
        task_id: run.task_id,
        run_id: run.id,
        at: yield* now,
        tokens: i64(meta?.pre_tokens) ?? before?.tokens ?? null,
        post_tokens: i64(meta?.post_tokens),
        max_tokens: before?.max_tokens ?? null,
        model: before?.model ?? null,
        source,
        duration_ms: i64(meta?.duration_ms),
      })
      const tokens = u64(meta?.post_tokens)
      if (tokens === null) return
      yield* repo.compactedTurn(run.id, tokens)
      yield* setTokens(run.task_id, tokens, null)
      yield* forget(run.task_id)
    })

    const recordTurn = Effect.fnUntraced(function* (run: RunRef, costUsd: number | null) {
      if (run.kind === "compact") return
      yield* forget(run.task_id)
      const turn = yield* db.tx(repo.takeTurn(run.id))
      if (turn === null || turn.end === null) return
      const ctx = yield* current(run.task_id)
      yield* repo.insertTurn({
        task_id: run.task_id,
        run_id: run.id,
        at: yield* now,
        tokens: turn.end,
        start_tokens: turn.start,
        max_tokens: ctx?.max_tokens ?? null,
        model: ctx?.model ?? null,
        cost_usd: costUsd,
      })
    })

    const onResult = Effect.fnUntraced(function* (task: TaskId, line: ResultLine) {
      const cur = yield* current(task)
      if (cur === null || cur.max_tokens !== null || !isRecord(line.modelUsage)) return
      const models = line.modelUsage
      const window =
        cur.model !== null && Object.hasOwn(models, cur.model)
          ? u64(field(models[cur.model], "contextWindow"))
          : (() => {
              const all = Object.values(models)
                .map((m) => u64(field(m, "contextWindow")))
                .filter((w): w is number => w !== null)
              return all.length > 0 ? Math.max(...all) : null
            })()
      if (window !== null) yield* save(task, withFields(cur, { max_tokens: window }))
    })

    const requestLine = Effect.gen(function* () {
      const id = `${REQUEST_PREFIX}${yield* random.uuidV4()}`
      return yield* toJson({ type: "control_request", request_id: id, request: { subtype: "get_context_usage", detail: "summary" } })
    })

    const onControlResponse = Effect.fnUntraced(function* (task: TaskId, line: ControlResponseLine) {
      const r = line.response
      if (r.request_id?.startsWith(REQUEST_PREFIX) !== true) return false
      if (r.subtype !== "success" || !isRecord(r.response)) return true
      const { gridRows: _grid, ...detail } = r.response
      const at = yield* now
      const old = yield* current(task)
      const total = u64(detail["totalTokens"])
      const model = detail["model"]
      yield* save(
        task,
        withFields(old ?? fresh(at), {
          ...(total === null ? {} : { tokens: total }),
          max_tokens: u64(detail["maxTokens"]) ?? old?.max_tokens ?? null,
          compact_at: detail["isAutoCompactEnabled"] === false ? null : u64(detail["autoCompactThreshold"]),
          ...(typeof model === "string" ? { model } : {}),
          updated_at: at,
          detail_at: at,
        }),
        yield* toJson(detail),
      )
      return true
    })

    return {
      onAssistant,
      onResult,
      recordTurn,
      onCompacted,
      requestLine,
      onControlResponse,
      onCodexUsage,
      clear: Effect.fn("ContextMeter.clear")(function* (task: TaskId) {
        yield* save(task, null, null)
      }),
      get: Effect.fn("ContextMeter.get")(function* (task: TaskId) {
        const t = yield* tasks.get(task)
        if (t === null) return yield* new TaskNotFound({ id: task })
        const raw = yield* repo.detail(task)
        const view: ContextView = { context: t.context, detail: raw === null ? null : (parseJson(raw) ?? null) }
        return view
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type ContextMeterShape = ContextMeter["Service"]
