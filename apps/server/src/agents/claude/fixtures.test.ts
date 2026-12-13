import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { initialState, type Item, type NewEvent, PermissionMode, type RequestResolution, type ThreadRequest, toThreadPermissionMode } from "@huntaway/contracts"
import type { ThreadScenarioData } from "@huntaway/testing"
import { Effect, Predicate, Result, Schema } from "effect"
import { type ClaudeLine, decodeLine } from "./lines.ts"
import { ASK_USER, EXIT_PLAN, requestForPrompt } from "./requests.ts"
import { appendEvents, at, expectedOf, loadScenarios, opt, thread } from "./tests/fixtureTest.ts"
import { jsonText } from "./tools.ts"
import { emptyState, type ItemMeta, type LineEffect, observe, stateFromItems, translate, type TranslateWarning, type TranslatorState } from "./translate.ts"

const entryOf = opt(
  Schema.Struct({
    dir: Schema.String,
    run: Schema.optionalKey(Schema.Finite),
    msg: Schema.optionalKey(Schema.Unknown),
    line: Schema.optionalKey(Schema.String),
  }),
)
const inUser = opt(
  Schema.Struct({
    type: Schema.Literal("user"),
    message: Schema.Struct({ content: Schema.Array(Schema.Struct({ text: Schema.optionalKey(Schema.String) })) }),
  }),
)
const inControl = opt(Schema.Struct({ type: Schema.Literal("control_request"), request: Schema.Struct({ subtype: Schema.String }) }))
const AnsResp = Schema.Struct({
  behavior: Schema.String,
  message: Schema.optionalKey(Schema.String),
  updatedInput: Schema.optionalKey(Schema.Unknown),
  updatedPermissions: Schema.optionalKey(Schema.Array(Schema.Unknown)),
})
const inAnswer = opt(
  Schema.Struct({ type: Schema.Literal("control_response"), response: Schema.Struct({ request_id: Schema.String, response: Schema.optionalKey(AnsResp) }) }),
)
const isMode = Schema.is(PermissionMode)

type Step =
  | { readonly _tag: "Line"; readonly line: ClaudeLine }
  | { readonly _tag: "User"; readonly text: string }
  | { readonly _tag: "Interrupt" }
  | { readonly _tag: "Spawn"; readonly run: number }
  | ({ readonly _tag: "Answer"; readonly requestId: string } & typeof AnsResp.Type)

const stepsOf = (data: ThreadScenarioData): ReadonlyArray<Step> =>
  data.session.flatMap((raw): ReadonlyArray<Step> => {
    const e = entryOf(raw)
    if (e === null) return []
    if (e.dir === "spawn") return [{ _tag: "Spawn", run: e.run ?? 1 }]
    if (e.dir === "in") {
      const user = inUser(e.msg)
      if (user !== null) return [{ _tag: "User", text: user.message.content.map((b) => b.text ?? "").join("") }]
      if (inControl(e.msg)?.request.subtype === "interrupt") return [{ _tag: "Interrupt" }]
      const answer = inAnswer(e.msg)
      const response = answer?.response.response
      return answer !== null && response !== undefined ? [{ _tag: "Answer", requestId: answer.response.request_id, ...response }] : []
    }
    if (e.dir !== "out") return []
    const decoded = decodeLine(e.line ?? jsonText(e.msg))
    return Result.isSuccess(decoded) ? [{ _tag: "Line", line: decoded.success }] : []
  })

const resolutionOf = (request: ThreadRequest, answer: Extract<Step, { _tag: "Answer" }>): RequestResolution => {
  const allow = answer.behavior === "allow"
  const msg = answer.message === undefined ? {} : { message: answer.message }
  if (request.type === "question") {
    if (!allow) return { outcome: "cancel", ...msg }
    const given = Predicate.isObject(answer.updatedInput) ? answer.updatedInput["answers"] : undefined
    const answers: Record<string, ReadonlyArray<string>> = {}
    if (Predicate.isObject(given)) {
      for (const q of request.questions) {
        const found = given[q.question] ?? given[q.id]
        if (typeof found === "string") answers[q.id] = [found]
        else if (Array.isArray(found)) answers[q.id] = found.filter((x): x is string => typeof x === "string")
      }
    }
    return { outcome: "answer", answers }
  }
  if (!allow) return { outcome: "deny", ...msg }
  const mode = (answer.updatedPermissions ?? []).flatMap((u) => (Predicate.isObject(u) && u["type"] === "setMode" && isMode(u["mode"]) ? [u["mode"]] : []))[0]
  return request.type === "plan" && mode !== undefined ? { outcome: "allow", permission_mode: toThreadPermissionMode(mode) } : { outcome: "allow" }
}

const replay = (data: ThreadScenarioData, steps: ReadonlyArray<Step>, rebuildAt?: number) => {
  const asks = (tool: string) => data.fixture["permissions"] === "ask" || tool === ASK_USER || tool === EXIT_PLAN
  let state: TranslatorState = emptyState
  let snapshot = initialState({ id: thread, harness: "claude", status: "idle", created_at: at })
  const metas = new Map<string, ItemMeta>()
  const warnings: Array<TranslateWarning> = []
  const effects: Array<LineEffect> = []
  const requests = new Map<string, ThreadRequest>()
  let [writeNo, turn, stopping] = [0, false, false]
  const board = (events: ReadonlyArray<NewEvent>) => {
    snapshot = appendEvents(snapshot, events)
    state = observe(state, events)
  }
  steps.forEach((step, i) => {
    if (i === rebuildAt) state = stateFromItems(snapshot.items, snapshot.requests, (id) => metas.get(id))
    switch (step._tag) {
      case "Spawn":
        if (step.run > 1) stopping = false
        return
      case "User":
        if (step.text !== "/compact") {
          board([
            {
              type: "item.added",
              item: { id: `legacy:${++writeNo}`, type: "user_message", text: step.text, created_at: at, ...(turn ? { steered: true } : {}) },
            },
          ])
        }
        turn = true
        return
      case "Interrupt":
        stopping = true
        return
      case "Answer": {
        const req = requests.get(step.requestId)
        if (req !== undefined) board([{ type: "request.resolved", request_id: req.id, resolution: resolutionOf(req, step) }])
        return
      }
      case "Line": {
        const { line } = step
        if (line.type === "control_request" && line.request.subtype === "can_use_tool" && "tool_name" in line.request) {
          const p = line.request
          if (!asks(p.tool_name)) return
          writeNo++
          const made = requestForPrompt(state, {
            id: line.request_id,
            tool_name: p.tool_name,
            input: p.input,
            tool_use_id: p.tool_use_id ?? undefined,
            created_at: at,
          })
          state = made.state
          warnings.push(...made.warnings)
          if (made.request === null) return
          requests.set(made.request.id, made.request)
          board([{ type: "request.opened", request: made.request }])
          return
        }
        const ending = line.type === "result"
        const t = translate(state, line, { writeNo: ++writeNo, at, ...(ending ? { turn: { cost: 0, stopping, compact: false } } : {}) })
        state = t.state
        snapshot = appendEvents(snapshot, t.events)
        for (const [id, meta] of t.metas) metas.set(id, meta)
        warnings.push(...t.warnings)
        effects.push(...t.effects)
        if (ending) [turn, stopping] = [false, false]
      }
    }
  })
  return { snapshot, metas, warnings, effects }
}

const BOARD_NOTICES = new Set(["session.new", "rewind", "hook", "retry"])
const normalize = (item: Item): unknown => {
  const { id, created_at: _c, metadata: _m, ...rest } = item
  const out: Record<string, unknown> = item.type === "tool_call" ? { id, ...rest } : rest
  if (item.type === "tool_call" && item.subagent !== undefined) {
    const { ended_at: _e, ...subagent } = item.subagent
    out["subagent"] = subagent
  }
  if (item.type === "tool_call" && item.changes !== undefined) out["changes"] = item.changes.map((c) => ({ path: c.path }))
  return out
}
const expectedItems = (items: ReadonlyArray<Item>) =>
  items
    .filter((i) => !(i.type === "notice" && i.code !== undefined && BOARD_NOTICES.has(i.code)) && !(i.type === "user_message" && i.text === "/compact"))
    .map(normalize)
const ourItems = (items: ReadonlyArray<Item>) => items.filter((i) => !(i.type === "notice" && i.code !== undefined && i.level !== "warning")).map(normalize)
const normReq = ({ id: _i, created_at: _c, metadata: _m, ...rest }: ThreadRequest): unknown => rest
const scenarios = loadScenarios("claude", stepsOf).pipe(Effect.provide(NodeServices.layer))

describe("the recorded Claude sessions", () => {
  it.effect("there are 22, each translates cleanly, plain-reply streams, and rebuilds match live", () =>
    Effect.gen(function* () {
      const all = yield* scenarios
      assert.strictEqual(all.length, 22)
      for (const { data, steps } of all) {
        const live = replay(data, steps)
        const want = expectedOf(data, "claude")
        assert.deepStrictEqual(ourItems(live.snapshot.items), expectedItems(want.items), `${data.name}: items`)
        assert.deepStrictEqual(live.snapshot.requests.map(normReq), want.requests.map(normReq), `${data.name}: requests`)
        assert.deepStrictEqual(live.warnings, [], `${data.name}: warnings`)
        for (let i = 0; i <= steps.length; i++) {
          const r = replay(data, steps, i)
          assert.deepStrictEqual(
            [r.snapshot.items, r.snapshot.requests, [...r.metas]],
            [live.snapshot.items, live.snapshot.requests, [...live.metas]],
            `${data.name}@${i}`,
          )
        }
      }
      const found = all.find((s) => s.data.name === "plain-reply") ?? assert.fail("no plain-reply")
      const { snapshot, effects } = replay(found.data, found.steps)
      const reply = snapshot.items.find((i) => i.type === "assistant_message")
      assert.strictEqual(effects.flatMap((e) => (e._tag === "PreviewText" ? [e.text] : [])).join(""), reply?.type === "assistant_message" ? reply.text : "")
      const sessAndEnd = effects.filter((e) => e._tag === "SessionStarted" || e._tag === "TurnEnded")
      assert.deepStrictEqual(sessAndEnd, [
        { _tag: "SessionStarted", sessionId: "f3ea1afc-611c-40e9-92cd-b9af43f70400", codeMode: false },
        { _tag: "TurnEnded", error: null, interrupted: false, usageLimit: false },
      ])
    }),
  )
})
