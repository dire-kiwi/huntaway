import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { initialState, type Item, type NewEvent, type RequestResolution, type Snapshot, type ThreadRequest } from "@huntaway/contracts"
import type { ThreadScenarioData } from "@huntaway/testing"
import { Effect, Predicate, Result, Schema } from "effect"
import type { ItemMeta } from "../../threads/model.ts"
import { requestForPrompt } from "../claude/requests.ts"
import { stateFromItems as claudeState } from "../claude/state.ts"
import { appendEvents, at, expectedOf, loadScenarios, opt, thread } from "../claude/tests/fixtureTest.ts"
import { displayCommand, field, strField } from "./items.ts"
import { type CodexLine, decodeValue, KEPT_METHODS } from "./lines.ts"
import { classify, CODEX_QUESTIONS } from "./requests.ts"
import { type CodexEffect, type CodexState, emptyState, numbered, observe, stateFromItems, translate } from "./translate.ts"

const entryOf = opt(Schema.Struct({ dir: Schema.String, msg: Schema.optionalKey(Schema.Unknown) }))
const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)
const isKept = (method: string) => KEPT_METHODS.some((m) => m === method)
const keyOf = (id: unknown): string => (typeof id === "number" ? `n${id}` : `s${String(id)}`)

type Step =
  | { readonly _tag: "Spawn"; readonly compact: boolean }
  | { readonly _tag: "User"; readonly text: string }
  | { readonly _tag: "Interrupt" }
  | { readonly _tag: "Answer"; readonly id: string; readonly result: unknown }
  | { readonly _tag: "Started"; readonly threadId: string }
  | { readonly _tag: "Request"; readonly id: string | number; readonly method: string; readonly params: unknown; readonly item: unknown }
  | { readonly _tag: "Line"; readonly line: CodexLine; readonly method: string; readonly threadId: string | null }

const stepsOf = (data: ThreadScenarioData): ReadonlyArray<Step> => {
  const entries = data.session.flatMap((raw) => {
    const e = entryOf(raw)
    return e === null ? [] : [e]
  })
  const items = new Map<string, unknown>()
  return entries.flatMap((entry, i): ReadonlyArray<Step> => {
    const m = entry.msg
    if (entry.dir === "spawn") {
      const first = entries
        .slice(i + 1)
        .find((l) => l.dir === "spawn" || (l.dir === "in" && ["turn/start", "thread/compact/start"].includes(strField(l.msg, "method") ?? "")))
      return [{ _tag: "Spawn", compact: first !== undefined && strField(first.msg, "method") === "thread/compact/start" }]
    }
    if (!isRecord(m) || (entry.dir !== "in" && entry.dir !== "out")) return []
    const method = strField(m, "method")
    if (entry.dir === "in") {
      if (method === "turn/start" || method === "turn/steer") {
        const input = field(m["params"], "input")
        return [{ _tag: "User", text: (Array.isArray(input) ? input : []).map((b: unknown) => strField(b, "text") ?? "").join("") }]
      }
      if (method === "turn/interrupt") return [{ _tag: "Interrupt" }]
      return method === null && "id" in m ? [{ _tag: "Answer", id: keyOf(m["id"]), result: field(m, "result") }] : []
    }
    if (method === null) {
      const result = field(m, "result")
      const started = strField(field(result, "thread"), "id")
      return started !== null && !isRecord(field(result, "turn")) ? [{ _tag: "Started", threadId: started }] : []
    }
    const item = field(m["params"], "item")
    const itemId = strField(item, "id")
    if (method === "item/started" && itemId !== null) items.set(itemId, item)
    const id = m["id"]
    if (typeof id === "number" || typeof id === "string") {
      const named = strField(m["params"], "itemId")
      return [{ _tag: "Request", id, method, params: m["params"] ?? null, item: named === null ? null : (items.get(named) ?? null) }]
    }
    if (!isKept(method)) return []
    const decoded = decodeValue(m)
    return Result.isSuccess(decoded) ? [{ _tag: "Line", line: decoded.success, method, threadId: strField(m["params"], "threadId") }] : []
  })
}

const resolutionOf = (request: ThreadRequest, result: unknown): RequestResolution => {
  const ok = field(result, "decision") === "accept" || field(result, "answers") !== null
  if (request.type !== "question") return ok ? { outcome: "allow" } : { outcome: "deny" }
  if (!ok) return { outcome: "cancel" }
  const given = field(result, "answers")
  const answers = Object.fromEntries(
    request.questions.map((q) => {
      const list = field(field(given, q.id), "answers")
      return [q.id, Array.isArray(list) ? list.filter((x: unknown): x is string => typeof x === "string") : []]
    }),
  )
  return { outcome: "answer", answers }
}

const ASKED: ReadonlySet<string> = new Set(["Bash", "ApplyPatch", CODEX_QUESTIONS])

const replay = (data: ThreadScenarioData, steps: ReadonlyArray<Step>, rebuildAt?: number) => {
  const asks = (tool: string) => data.fixture["permissions"] === "ask" || tool === CODEX_QUESTIONS
  let state: CodexState = emptyState
  let snapshot = initialState({ id: thread, harness: "codex", status: "idle", created_at: at })
  const metas = new Map<string, ItemMeta>()
  const effects: Array<CodexEffect> = []
  const asked = new Map<string, ThreadRequest>()
  let session: string | null = null
  let [writeNo, turn, compact, stopping, sawResult] = [0, false, false, false, false]
  const board = (events: ReadonlyArray<NewEvent>) => {
    snapshot = appendEvents(snapshot, events)
    state = observe(state, events)
  }
  const line = (l: CodexLine) => {
    const t = translate(state, l, { session, compact, at, writeNo: numbered(l) ? ++writeNo : 0, stopping, sawResult })
    state = t.state
    snapshot = appendEvents(snapshot, t.events)
    for (const [id, meta] of t.metas) metas.set(id, meta)
    assert.deepStrictEqual(t.warnings, [], `${data.name}: warnings`)
    for (const e of t.effects) {
      effects.push(e)
      if (e._tag === "SessionStarted") session = e.sessionId
      if (e._tag === "Notice")
        board([{ type: "item.added", item: { id: `legacy:${++writeNo}`, type: "notice", level: "warning", text: e.text, created_at: at } }])
      if (e._tag === "TurnEnded") [sawResult, stopping] = [true, false]
    }
  }
  steps.forEach((step, i) => {
    if (i === rebuildAt) state = stateFromItems(snapshot.items)
    switch (step._tag) {
      case "Spawn":
        ;[compact, stopping, sawResult] = [step.compact, false, false]
        return
      case "User":
        board([
          {
            type: "item.added",
            item: { id: `legacy:${++writeNo}`, type: "user_message", text: step.text, created_at: at, ...(turn ? { steered: true } : {}) },
          },
        ])
        turn = true
        return
      case "Interrupt":
        stopping = true
        return
      case "Answer": {
        const req = asked.get(step.id)
        if (req !== undefined) board([{ type: "request.resolved", request_id: req.id, resolution: resolutionOf(req, step.result) }])
        return
      }
      case "Started":
        if (session === null) line({ _tag: "Notification", method: "thread/started", params: { thread: { id: step.threadId } }, emittedAtMs: null })
        return
      case "Request": {
        const c = classify({ id: step.id, method: step.method, params: step.params, item: step.item })
        if (c._tag !== "Prompt" || !ASKED.has(c.tool_name) || !asks(c.tool_name)) return
        writeNo++
        const made = requestForPrompt(
          claudeState(snapshot.items, snapshot.requests, () => undefined),
          { id: `r-${keyOf(step.id)}`, tool_name: c.tool_name, input: c.input, tool_use_id: c.tool_use_id ?? undefined, created_at: at },
        )
        if (made.request === null) return
        asked.set(keyOf(step.id), made.request)
        board([{ type: "request.opened", request: made.request }])
        return
      }
      case "Line":
        if (step.method === "turn/completed" && step.threadId === session) turn = false
        line(step.line)
    }
  })
  return { snapshot, metas, effects }
}

const shape = (i: Item): Record<string, unknown> => {
  const out: Record<string, unknown> = { type: i.type, ...(i.parent_id !== undefined ? { child: true } : {}) }
  if (i.type === "user_message") return { ...out, text: i.text, ...(i.steered === true ? { steered: true } : {}) }
  if (i.type === "assistant_message" || i.type === "reasoning") return { ...out, text: i.text }
  if (i.type === "notice") return { ...out, level: i.level }
  if (i.type === "turn_result") return { ...out, ok: i.ok, ...(i.interrupted === true ? { interrupted: true } : {}) }
  if (i.type === "compaction") return out
  out["kind"] = i.kind
  out["status"] = i.status
  for (const k of ["command", "path", "query", "url", "server"] as const) if (i[k] !== undefined) out[k] = i[k]
  if (i.changes !== undefined) out["changes"] = i.changes.map((c) => `${c.op} ${c.path}`)
  if (i.todos !== undefined) out["todos"] = i.todos
  if (i.result !== undefined && i.kind !== "edit" && i.status !== "denied") out["result"] = i.result.content
  if (i.subagent !== undefined) out["subagent"] = i.subagent.status
  return out
}

const theirs = (s: Snapshot) =>
  s.items
    .filter(
      (i) =>
        !(i.type === "notice" && i.code !== undefined && ["session.new", "rewind"].includes(i.code)) &&
        !(i.type === "user_message" && i.text === "/compact") &&
        !(i.type === "tool_call" && i.name === CODEX_QUESTIONS),
    )
    .map((i) => {
      const out = shape(i)
      if (i.type !== "tool_call") return out
      if (i.kind === "app") out["kind"] = "other"
      if (i.command !== undefined) out["command"] = displayCommand(strField(i.input, "command") ?? "")
      return out
    })

const COLLAB = new Set(["wait", "sendInput", "followupTask", "sendMessage", "resumeAgent", "closeAgent", "interruptAgent"])
const ours = (s: Snapshot, scenario: string) =>
  s.items
    .filter(
      (i, n, all) =>
        !(i.type === "tool_call" && i.kind === "other" && COLLAB.has(i.name)) &&
        !(scenario === "plan" && ((i.type === "user_message" && n > 0) || (i.type === "turn_result" && n < all.length - 1))),
    )
    .map(shape)
const reqShape = (r: ThreadRequest) => ({
  type: r.type,
  kind: r.type === "permission" ? r.kind : undefined,
  outcome: r.resolution?.outcome,
  answers: r.resolution?.outcome === "answer" ? r.resolution.answers : undefined,
})
const scenarios = loadScenarios("codex", stepsOf).pipe(Effect.provide(NodeServices.layer))

describe("the recorded Codex sessions", () => {
  it.effect("there are 20, each translates cleanly, plain-reply/interrupt emit effects, and rebuilds match live", () =>
    Effect.gen(function* () {
      const all = yield* scenarios
      assert.strictEqual(all.length, 20)
      for (const { data, steps } of all) {
        const live = replay(data, steps)
        const want = expectedOf(data, "codex")
        assert.deepStrictEqual(ours(live.snapshot, data.name), theirs(want), `${data.name}: items`)
        assert.deepStrictEqual(live.snapshot.requests.map(reqShape), want.requests.filter((r) => r.type !== "plan").map(reqShape), `${data.name}: requests`)
        for (let i = 0; i <= steps.length; i++) {
          const r = replay(data, steps, i)
          assert.deepStrictEqual([r.snapshot.items, [...r.metas]], [live.snapshot.items, [...live.metas]], `${data.name}@${i}`)
        }
      }
      const plain = all.find((s) => s.data.name === "plain-reply") ?? assert.fail("no plain-reply")
      const pr = replay(plain.data, plain.steps)
      assert.deepStrictEqual(
        pr.effects.filter((e) => e._tag === "TurnEnded"),
        [{ _tag: "TurnEnded", error: null, interrupted: false, usageLimit: false }],
      )
      const prChecks = [
        pr.effects.filter((e) => e._tag === "SessionStarted").length,
        pr.snapshot.items.at(-1)?.type,
        pr.effects.some((e) => e._tag === "PreviewText"),
      ]
      assert.deepStrictEqual(prChecks, [1, "turn_result", true])
      const intr = all.find((s) => s.data.name === "interrupt") ?? assert.fail("no interrupt")
      assert.deepStrictEqual(
        replay(intr.data, intr.steps).effects.filter((e) => e._tag === "TurnEnded"),
        [{ _tag: "TurnEnded", error: "The turn was interrupted", interrupted: true, usageLimit: false }],
      )
    }),
  )
})
